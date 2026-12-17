use super::super::{ExecutionCondition, ExecutionConditionKind as K};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::super::memo::{ConditionMemo, cached_condition};
use super::scope::{RewriteMap, RewriteMemo};

impl ExecutionCondition {
    pub(crate) fn substitute(
        &self,
        input: &impl Fn(&crate::execution_guarantees::ValueName) -> Self,
        result: &Self,
    ) -> Self {
        self.substitute_values(
            &|condition| match condition.kind() {
                K::Input(name) => Some(input(name)),
                K::Result => Some(result.clone()),
                _ => None,
            },
            &ConditionMemo::default(),
        )
    }

    pub(super) fn substitute_values(
        &self,
        replace: &impl Fn(&Self) -> Option<Self>,
        memo: &ConditionMemo<Self>,
    ) -> Self {
        rewritten(memo, self, || self.substitute_values_inner(replace, memo))
    }

    fn substitute_values_inner(&self, replace: &impl Fn(&Self) -> Option<Self>, memo: &ConditionMemo<Self>) -> Self {
        if let Some(value) = replace(self) {
            return self.reuse_unchanged(value);
        }

        let rewritten = match self.kind() {
            // Immutable epoch origins and admitted entry facts are substitution boundaries.
            K::ScalarValue(_)
            | K::PostState(_, _)
            | K::InitializedSnapshot(_, _, _)
            | K::Entry { captured: true, .. } => self.clone(),
            K::Predicate(predicate, substitution, operands) => Self::predicate(
                *predicate,
                *substitution,
                operands
                    .iter()
                    .map(|operand| operand.substitute_values(replace, memo).argument_value(operand.is_reference()))
                    .collect(),
            ),
            _ => self.map_children(|child| child.substitute_values(replace, memo)),
        };

        self.reuse_unchanged(rewritten)
    }

    pub(crate) fn capture_entry(
        &self,
        input: &impl Fn(&crate::execution_guarantees::ValueName) -> Self,
        trusted: &BTreeSet<(Self, bool)>,
        ordinary: &BTreeSet<(Self, bool)>,
    ) -> Self {
        let rewritten = match self.kind() {
            K::Entry { condition, captured: false } => {
                let condition = condition.substitute(input, &Self::unknown());

                let condition = match condition.prove_trusted(trusted, ordinary) {
                    Some(value) => Self::boolean(value),
                    None if condition.observes_live(None) => Self::unknown(),
                    None => condition,
                };

                Self::new(K::Entry { condition: Arc::new(condition), captured: true })
            }
            K::Operation(operator, operands) => Self::operation(
                *operator,
                operands
                    .iter()
                    .map(|operand| operand.capture_entry(input, trusted, ordinary))
                    .collect(),
            ),
            _ => self.clone(),
        };

        self.reuse_unchanged(rewritten)
    }

    pub(crate) fn with_equalities(&self, replacements: &BTreeMap<Self, Self>) -> Self {
        EqualityRewrite {
            values: RewriteMap::new(replacements),
            owners: None,
            memo: &RewriteMemo::default(),
        }
        .value(self)
    }
}

/// Follows replacements to the value that stands for all its equals. Replacements never form a cycle.
fn resolve_equality(
    value: &ExecutionCondition,
    replacements: &std::collections::BTreeMap<ExecutionCondition, ExecutionCondition>,
) -> ExecutionCondition {
    let mut value = value.clone();

    while let Some(replacement) = replacements.get(&value) {
        if replacement == &value {
            break;
        }

        value = replacement.clone();
    }

    value
}

/// Rewrites a condition and remembers the result, so a part that it uses many times is rewritten once.
fn rewritten(
    memo: &ConditionMemo<ExecutionCondition>,
    condition: &ExecutionCondition,
    rewrite: impl FnOnce() -> ExecutionCondition,
) -> ExecutionCondition {
    // Rewriting a few levels again costs less than remembering them.
    if condition.depth() < 4 {
        return rewrite();
    }

    cached_condition(memo, condition, rewrite)
}

#[derive(Clone, Copy)]
enum MapRole {
    Value,
    Owner,
}

/// Replaces values by equal ones. Where paths join, owners have replacements of their own.
#[derive(Clone, Copy)]
pub(super) struct EqualityRewrite<'a> {
    pub(super) values: RewriteMap<'a>,
    pub(super) owners: Option<RewriteMap<'a>>,
    pub(super) memo: &'a RewriteMemo,
}

impl EqualityRewrite<'_> {
    pub(super) fn value(&self, value: &ExecutionCondition) -> ExecutionCondition {
        if !self.changes(MapRole::Value) {
            return value.clone();
        }

        self.rewrite(value, MapRole::Value)
    }

    fn changes(&self, role: MapRole) -> bool {
        self.replacements(role).changed || self.owners.is_some_and(|owners| owners.changed)
    }

    fn replacements(&self, role: MapRole) -> RewriteMap<'_> {
        match (role, self.owners) {
            (MapRole::Owner, Some(owners)) => owners,
            _ => self.values,
        }
    }

    fn owner(&self, owner: &ExecutionCondition) -> ExecutionCondition {
        if self.owners.is_none_or(|owners| !owners.changed) {
            return owner.clone();
        }

        self.rewrite(owner, MapRole::Owner)
    }

    fn rewrite(&self, value: &ExecutionCondition, role: MapRole) -> ExecutionCondition {
        // An unchanged complete observation shields its components from ancestor renaming.
        if self.replacements(role).entries.get(value) == Some(value) {
            return value.clone();
        }

        let memo = match role {
            MapRole::Value => &self.memo.values,
            MapRole::Owner => &self.memo.owners,
        };

        rewritten(memo, value, || value.reuse_unchanged(self.rewrite_parts(value, role)))
    }

    fn rewrite_parts(&self, value: &ExecutionCondition, role: MapRole) -> ExecutionCondition {
        let replacements = self.replacements(role).entries;
        let joins = self.owners.is_some();

        // A join map supplies complete destination observations. Their contents
        // can still name copied data from the predecessor.
        let value = if joins {
            if let Some(reached) = replacements.get(value) {
                return reached.clone();
            }

            value.clone()
        } else {
            resolve_equality(value, replacements)
        };

        let rewrite_all = |operands: &[ExecutionCondition]| -> Vec<_> {
            operands.iter().map(|operand| self.rewrite(operand, role)).collect()
        };

        let value = match value.kind() {
            K::CapturedValue { value, storage } => self.rewrite(value, role).captured_value(storage.clone()),
            K::DeferredValue { value, frame } if joins => {
                let value = self.rewrite(value, role);

                let frame = if self.memo.rebind_frames {
                    frame.rebind_input_conditions(&|value| self.rewrite(value, role), &|owner| self.owner(owner))
                } else {
                    Arc::clone(frame)
                };

                value.with_deferred_value(frame)
            }
            K::StorageValue(operation, operands) => {
                ExecutionCondition::storage_value(*operation, rewrite_all(operands).into())
            }
            K::Discriminant(value) => self.rewrite(value, role).discriminant(),
            K::Descriptor(kind, value) => self.owner(value).descriptor(*kind),
            K::ValueAlias(left, right) => {
                ExecutionCondition::value_alias(self.rewrite(left, role), self.rewrite(right, role))
            }
            K::Trusted(child) if !joins => value.map_wrapped_child(
                child,
                |child| {
                    // Ordinary Boolean equalities cannot rename the predicate that owns trusted authority.
                    match child.kind() {
                        K::Predicate(predicate, substitution, operands) => {
                            ExecutionCondition::predicate(*predicate, *substitution, rewrite_all(operands))
                        }
                        _ => child.clone(),
                    }
                },
                K::Trusted,
            ),
            K::VariantTest(variant, value) => self.rewrite(value, role).matches_variant(*variant),
            K::Borrowed(value) if joins => self.rewrite(value, role).borrowed(),
            K::Entry { captured: true, .. } if joins => value.clone(),
            // Equal contents do not equate the physical referents of borrowed observations.
            K::Borrowed(_) => value.clone(),
            K::Entry { .. } | K::Tagged(..) | K::Present(_) | K::Constructed(..) | K::Trusted(_) => {
                value.map_children(|child| self.rewrite(child, role))
            }
            K::Input(name) if joins => {
                let mut rewritten = None;

                // Input paths compact projections into their name. An owned root
                // rename must reach those fields just as it reaches Projection nodes.
                for length in (0..name.projections.len()).rev() {
                    let mut prefix = name.clone();

                    prefix.projections = name.projections[..length].into();

                    let prefix = ExecutionCondition::new(crate::ExecutionConditionKind::Input(prefix));

                    if replacements.contains_key(&prefix) {
                        let root = self.rewrite(&prefix, role);

                        rewritten = Some(
                            name.projections[length..]
                                .iter()
                                .fold(root, |value, field| value.project(*field)),
                        );

                        break;
                    }
                }

                rewritten.unwrap_or_else(|| value.clone())
            }
            K::Projection(field, base) => self.rewrite(base, role).project(*field),
            K::Observation { owner, contents, kind } => ExecutionCondition::observe_retaining(
                self.owner(owner),
                self.rewrite(contents, role),
                *kind,
                Some(&value),
            ),
            K::Operation(operator, operands) => ExecutionCondition::operation(*operator, rewrite_all(operands)),
            K::Predicate(predicate, substitution, operands) => {
                ExecutionCondition::predicate(*predicate, *substitution, rewrite_all(operands))
            }
            K::Call(callable, implementation, witnesses, operands, returned) => ExecutionCondition::call(
                *callable,
                *implementation,
                witnesses.iter().copied(),
                rewrite_all(operands),
                *returned,
            ),
            _ => value.clone(),
        };

        if joins {
            value
        } else {
            resolve_equality(&value, replacements)
        }
    }
}
