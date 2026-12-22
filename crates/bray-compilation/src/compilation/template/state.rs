use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundAssignmentExpression, BoundAssignmentOperator, BoundExpressionId, CheckedTemplateNodeId,
    CheckedTemplateOperation, OperatorTarget, SelectedOperation, SemanticSelection, StorageIdentityId,
};
use bray_symbols::TypeId;

use super::build::SourceTemplateBuilder;
use super::place::Location;
use crate::fact::FactQueryError;

/// What has a value that changes while the code runs.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum StateOwner {
    /// All variables that a mutable borrow can name.
    Memory,
    /// One variable that no mutable borrow names.
    Variable(StorageIdentityId),
}

impl From<StorageIdentityId> for StateOwner {
    fn from(root: StorageIdentityId) -> Self {
        Self::Variable(root)
    }
}

pub(super) enum StateChange {
    Introduced(StateOwner),
    Assigned(StateOwner, CheckedTemplateNodeId),
}

#[derive(Default)]
pub(super) struct StateUpdates {
    pub(super) outer: BTreeMap<StateOwner, CheckedTemplateNodeId>,
    pub(super) local: BTreeMap<StateOwner, CheckedTemplateNodeId>,
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(super) fn materialize(&mut self, value: CheckedTemplateNodeId) -> CheckedTemplateNodeId {
        let ty = self.nodes[usize::try_from(value.raw()).expect("checked initializer fits host")].ty();

        let id = bray_bound_tree::CheckedTemplateTemporaryId::new(super::build::index(self.temporaries.len()));

        self.temporaries.push(bray_bound_tree::CheckedTemplateTemporary::new(value, ty));

        self.push_node(CheckedTemplateOperation::Temporary(id), ty)
    }

    pub(super) fn projected_type(
        &self,
        owner: TypeId,
        projection: bray_bound_tree::StorageProjection,
    ) -> Result<TypeId, FactQueryError> {
        let projected = bray_checker::projected_storage_type(self.checker.context(), owner, projection)?;

        assert!(
            !projected.diagnostics().has_errors(),
            "checked state projection retains valid declarations"
        );

        Ok(projected
            .value()
            .expect("checked inline state projection retains its component type"))
    }

    pub(super) fn introduce_state(&mut self, root: impl Into<StateOwner>, value: CheckedTemplateNodeId) {
        let root = root.into();

        assert!(
            self.state_values.insert(root, value).is_none(),
            "source owner has one state birth"
        );

        self.state_changes.push(StateChange::Introduced(root));
    }

    pub(super) fn retained_updates(&self, checkpoint: usize) -> BTreeMap<StateOwner, CheckedTemplateNodeId> {
        let introduced = self.state_changes[checkpoint..]
            .iter()
            .filter_map(|change| match change {
                StateChange::Introduced(root) => Some(*root),
                StateChange::Assigned(..) => None,
            })
            .collect::<std::collections::BTreeSet<_>>();

        self.state_changes[checkpoint..]
            .iter()
            .filter_map(|change| match change {
                StateChange::Assigned(root, _) if !introduced.contains(root) => Some((*root, self.state_values[root])),
                _ => None,
            })
            .collect()
    }

    /// Returns the states that the owners changed since `checkpoint` had there.
    pub(super) fn states_at(&self, checkpoint: usize) -> BTreeMap<StateOwner, CheckedTemplateNodeId> {
        let mut introduced = std::collections::BTreeSet::new();
        let mut states = BTreeMap::new();

        for change in &self.state_changes[checkpoint..] {
            match change {
                StateChange::Introduced(root) => {
                    introduced.insert(*root);
                }
                StateChange::Assigned(root, previous) if !introduced.contains(root) => {
                    states.entry(*root).or_insert(*previous);
                }
                StateChange::Assigned(..) => {}
            }
        }

        states
    }

    pub(super) fn assign_state(&mut self, target: impl Into<StateOwner>, value: CheckedTemplateNodeId) {
        let target = target.into();

        let previous = self
            .state_values
            .insert(target, value)
            .expect("a mutable template binding has its entry value");

        self.state_changes.push(StateChange::Assigned(target, previous));
    }

    /// Restores the enclosing state and distinguishes surviving owners from branch-local births.
    pub(super) fn take_state_updates(&mut self, checkpoint: usize) -> StateUpdates {
        let mut updates = StateUpdates::default();

        while self.state_changes.len() > checkpoint {
            match self.state_changes.pop().expect("state checkpoint lies within its change log") {
                StateChange::Assigned(root, previous) => {
                    let value = self
                        .state_values
                        .insert(root, previous)
                        .expect("assigned owner retains its state");

                    updates.outer.entry(root).or_insert(value);
                }
                StateChange::Introduced(root) => {
                    let initial = self.state_values.remove(&root).expect("introduced owner retains its state");

                    let value = updates.outer.remove(&root).unwrap_or(initial);

                    updates.local.insert(root, value);
                }
            }
        }

        updates
    }

    /// Commits the result and surviving owner states through one guarded operation.
    pub(super) fn commit_choice(
        &mut self,
        condition: CheckedTemplateNodeId,
        when_true: CheckedTemplateNodeId,
        when_false: CheckedTemplateNodeId,
        ty: TypeId,
        true_updates: BTreeMap<StateOwner, CheckedTemplateNodeId>,
        false_updates: BTreeMap<StateOwner, CheckedTemplateNodeId>,
    ) -> CheckedTemplateNodeId {
        let roots = true_updates
            .keys()
            .chain(false_updates.keys())
            .copied()
            .collect::<std::collections::BTreeSet<_>>();

        let mut outputs = Vec::new();
        let mut committed = Vec::new();

        for root in roots {
            let baseline = self.state_values.get(&root).copied();
            let left = true_updates.get(&root).copied().or(baseline);
            let right = false_updates.get(&root).copied().or(baseline);

            if left == right {
                if let Some(value) = left {
                    self.commit_state(root, value);
                }
            } else {
                let value = left.or(right).expect("changed owner exists on at least one branch");

                let ty = self.nodes[usize::try_from(value.raw()).expect("checked output fits host")].ty();

                committed.push((root, ty));
                outputs.push((left, right));
            }
        }

        if outputs.is_empty() {
            return self.select_value(condition, when_true, when_false, ty);
        }

        let operation = self.push_node(
            CheckedTemplateOperation::Conditional {
                condition,
                when_true,
                when_false,
                state_outputs: outputs.into(),
            },
            ty,
        );

        for (ordinal, (root, ty)) in committed.into_iter().enumerate() {
            let value = self.push_node(
                CheckedTemplateOperation::StateAfter {
                    operation,
                    ordinal: u32::try_from(ordinal).expect("state output fits its ordinal"),
                },
                ty,
            );

            self.commit_state(root, value);
        }

        operation
    }

    fn commit_state(&mut self, root: StateOwner, value: CheckedTemplateNodeId) {
        if self.state_values.contains_key(&root) {
            self.assign_state(root, value);
        } else {
            self.introduce_state(root, value);
        }
    }

    pub(super) fn assignment(
        &mut self,
        expression: BoundExpressionId,
        assignment: &BoundAssignmentExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let [destination, source] = assignment.operands() else {
            panic!("checked assignment has its destination and source");
        };

        // The destination, with its indices, is found before the source is evaluated.
        let destination = self.location(*destination)?;
        let target = self.location_type(&destination);

        let changed = match destination {
            Location::Variable { root, parts } => {
                let base = self
                    .current_state(root)
                    .expect("a variable has a value where the code names it");

                let component = self.part_of(base, &parts);
                let previous = self.snapshot(component);
                let value = self.assigned_value(expression, assignment, *source, |_| previous)?;
                let value = self.converted(value, target)?;

                // The source can change another part of the same variable.
                let subject = self
                    .current_state(root)
                    .expect("a variable has a value where the code names it");

                let changed = self.push_node(
                    CheckedTemplateOperation::Update { subject, base, component, value },
                    self.node_type(subject),
                );

                self.assign_state(root, changed);

                changed
            }
            Location::Place(place) => {
                let value = self.assigned_value(expression, assignment, *source, |builder| builder.load(place))?;
                let value = self.converted(value, target)?;

                self.store(place, value)
            }
            Location::Value(value) => self.unheld_place(value)?,
        };

        let value = self.unit_node(ty);

        Ok(CheckedTemplateOperation::Sequence { before: changed, value })
    }

    /// Builds the value that an assignment stores. `previous` reads the value that a compound assignment starts from.
    fn assigned_value(
        &mut self,
        expression: BoundExpressionId,
        assignment: &BoundAssignmentExpression,
        source: BoundExpressionId,
        previous: impl FnOnce(&mut Self) -> CheckedTemplateNodeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        if assignment.operator() == BoundAssignmentOperator::Assign {
            return self.expression(source);
        }

        let left = previous(self);
        let right = self.operand(source)?;

        let Some(SemanticSelection::Operation(SelectedOperation::CompoundAssignment(selected))) =
            self.selections.expression(expression)
        else {
            panic!("checked compound assignment retains its exact operator");
        };

        let OperatorTarget::BuiltIn(operator) = selected.target() else {
            panic!("admitted compound assignment retains its scalar operator");
        };

        let operation =
            super::build::binary_operator(operator).expect("admitted compound assignment has a binary operation");

        Ok(self.push_node(
            CheckedTemplateOperation::MachineBinary { operation, left, right },
            selected.value_type(),
        ))
    }
}
