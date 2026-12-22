use super::ExecutionCondition;
use super::traversal::{NodeIdentity, visit_once};
use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use std::collections::HashSet;

impl ExecutionCondition {
    /// Reading a stored reference preserves its own referent instead of rebasing it on the container.
    pub(super) fn projected_observation(kind: ObservationKind, selected: Self, owner: impl FnOnce() -> Self) -> Self {
        if selected.ownership_identity().is_some_and(|(is_borrowed, _)| is_borrowed) {
            return selected;
        }

        match kind {
            ObservationKind::Scalar => Self::scalar_observation(owner(), selected),
            ObservationKind::Reference
                if selected.observation_kind() == Some(ObservationKind::Scalar)
                    || matches!(
                        selected.kind(),
                        crate::ExecutionConditionKind::Boolean(_) | crate::ExecutionConditionKind::Literal(_)
                    ) =>
            {
                Self::scalar_observation(owner(), selected)
            }
            ObservationKind::Reference => Self::reference_value(owner().borrowed(), selected),
        }
    }

    /// The copied descriptor, independently of its scalar slot and reached contents.
    pub(crate) fn descriptor_identity(&self) -> &Self {
        use crate::ExecutionConditionKind as Kind;

        let mut pointer = self;

        loop {
            pointer = match pointer.kind() {
                Kind::Observation { contents: value, kind: ObservationKind::Scalar, .. } | Kind::Borrowed(value) => {
                    value
                }
                _ => return pointer.owner_identity(),
            };
        }
    }

    /// The carrier's identity survives changes to the component snapshot.
    pub(crate) fn owner_identity(&self) -> &Self {
        let mut value = self;

        loop {
            match value.kind() {
                crate::ExecutionConditionKind::Constructed(base, _) => value = base,
                crate::ExecutionConditionKind::Observation { owner: base, .. }
                    if **base != ExecutionCondition::unknown() =>
                {
                    value = base
                }
                crate::ExecutionConditionKind::Tagged(_, base) | crate::ExecutionConditionKind::Present(base) => {
                    value = base
                }
                _ => {
                    if let Some(payload) = value.nullable_payload_snapshot() {
                        value = payload;
                    } else {
                        break;
                    }
                }
            }
        }

        value
    }

    /// The current owner's identity after following its loan, without its contents.
    pub(crate) fn referent_owner_identity(&self) -> Self {
        self.owner_identity().clone().into_referent().owner_identity().clone()
    }

    /// The identity of the owner that this value names, and whether it is reached through a borrow.
    pub(crate) fn ownership_identity(&self) -> Option<(bool, &Self)> {
        let mut value = self;
        let identity = self.owner_identity();
        let mut is_borrowed = false;

        loop {
            match value.kind() {
                crate::ExecutionConditionKind::Observation { kind: ObservationKind::Scalar, .. } => return None,
                crate::ExecutionConditionKind::Observation { owner, kind: ObservationKind::Reference, .. } => {
                    is_borrowed = true;
                    value = owner;
                }
                crate::ExecutionConditionKind::Borrowed(referent) => {
                    is_borrowed = true;
                    value = referent;
                }
                crate::ExecutionConditionKind::Constructed(owner, _)
                | crate::ExecutionConditionKind::Tagged(_, owner)
                | crate::ExecutionConditionKind::Present(owner) => value = owner,
                crate::ExecutionConditionKind::Projection(_, parent) => {
                    value = value.nullable_payload_snapshot().unwrap_or(parent);
                }
                crate::ExecutionConditionKind::Element(sequence, _)
                | crate::ExecutionConditionKind::Slice { sequence, .. } => value = sequence,
                // A constant has no storage. Each variable that starts as the constant is its own owner.
                crate::ExecutionConditionKind::Input(name) if name.is_constant() => return None,
                crate::ExecutionConditionKind::Input(_)
                | crate::ExecutionConditionKind::Expression(_)
                | crate::ExecutionConditionKind::Result => return Some((is_borrowed, identity)),
                _ => return None,
            }
        }
    }

    pub(crate) fn observation_path(&self) -> Option<(Self, Vec<bray_bound_tree::StorageProjection>)> {
        let mut value = self;
        let mut path = Vec::new();

        loop {
            match value.kind() {
                crate::ExecutionConditionKind::Projection(component, parent) => {
                    path.push(*component);
                    value = parent;
                }
                crate::ExecutionConditionKind::Input(name) => {
                    path.reverse();

                    let mut full_path = name.projections.to_vec();

                    full_path.extend(path);

                    let mut root = name.clone();

                    root.projections = std::sync::Arc::new([]);

                    return Some((ExecutionCondition::new(crate::ExecutionConditionKind::Input(root)), full_path));
                }
                crate::ExecutionConditionKind::Constructed(base, _)
                | crate::ExecutionConditionKind::Observation { owner: base, .. }
                    if **base != ExecutionCondition::unknown() =>
                {
                    value = base
                }
                crate::ExecutionConditionKind::Tagged(_, base) | crate::ExecutionConditionKind::Present(base) => {
                    value = base
                }
                crate::ExecutionConditionKind::Expression(_) | crate::ExecutionConditionKind::Result => {
                    path.reverse();

                    return Some((value.clone(), path));
                }
                _ => return None,
            }
        }
    }

    fn overlaps_observation(&self, other: &Self) -> bool {
        match (self.observation_path(), other.observation_path()) {
            (Some((root, path)), Some((other_root, other_path))) => {
                root == other_root && (path.starts_with(&other_path) || other_path.starts_with(&path))
            }
            _ => false,
        }
    }

    pub(crate) fn is_owned_projection_of(&self, owner: &Self) -> bool {
        let Some((is_borrowed, owner)) = owner.ownership_identity() else {
            return false;
        };

        let Some((is_own_borrowed, _)) = self.ownership_identity() else {
            return false;
        };

        if is_borrowed != is_own_borrowed {
            return false;
        }

        if is_borrowed {
            return matches!((indexed_path(self), indexed_path(owner)),
                (Some((root, path)), Some((other, prefix))) if root == other && path.starts_with(&prefix));
        }

        self.ownership_ancestors().any(|value| {
            value == owner || matches!((value.kind(), owner.kind()), (crate::ExecutionConditionKind::Input(value), crate::ExecutionConditionKind::Input(owner)) if owner.contains(value))
        })
    }

    /// Traverses actual containing value observations.
    fn ownership_ancestors(&self) -> impl Iterator<Item = &Self> {
        std::iter::successors(Some(self.owner_identity()), |value| match value.kind() {
            crate::ExecutionConditionKind::Projection(_, parent)
            | crate::ExecutionConditionKind::Tagged(_, parent)
            | crate::ExecutionConditionKind::Present(parent) => Some(parent.owner_identity()),
            _ => None,
        })
    }

    /// Returns the exact input places observed by this checked condition.
    pub fn inputs(&self) -> Vec<&crate::ValueName> {
        let mut pending = vec![self];
        let mut inputs = Vec::new();

        while let Some(condition) = pending.pop() {
            match condition.kind() {
                crate::ExecutionConditionKind::Input(name) => inputs.push(name),
                crate::ExecutionConditionKind::Operation(_, operands)
                | crate::ExecutionConditionKind::Predicate(_, operands)
                | crate::ExecutionConditionKind::Call(_, _, _, operands, _) => pending.extend(operands.iter()),
                crate::ExecutionConditionKind::Tagged(_, value)
                | crate::ExecutionConditionKind::VariantTest(_, value)
                | crate::ExecutionConditionKind::Projection(_, value)
                | crate::ExecutionConditionKind::Trusted(value)
                | crate::ExecutionConditionKind::Borrowed(value)
                | crate::ExecutionConditionKind::Descriptor(_, value)
                | crate::ExecutionConditionKind::Present(value)
                | crate::ExecutionConditionKind::Entry { condition: value, .. } => pending.push(value),
                crate::ExecutionConditionKind::Observation { owner, contents: value, .. } => {
                    pending.extend([owner.as_ref(), value.as_ref()])
                }
                crate::ExecutionConditionKind::Constructed(base, fields) => {
                    pending.push(base);

                    pending.extend(fields.iter().map(|(_, value)| value))
                }
                crate::ExecutionConditionKind::Every { .. }
                | crate::ExecutionConditionKind::Element(..)
                | crate::ExecutionConditionKind::Slice { .. } => pending.extend(condition.children()),
                _ => {}
            }
        }

        inputs
    }

    /// Returns independent clauses while preserving the guards within each clause.
    pub fn conjuncts(&self) -> impl Iterator<Item = &Self> {
        let mut pending = vec![self];

        std::iter::from_fn(move || {
            loop {
                let condition = pending.pop()?;

                if let crate::ExecutionConditionKind::Operation(bray_bound_tree::BoundOperator::LogicalAnd, operands) =
                    condition.kind()
                {
                    pending.extend(operands.iter());
                } else {
                    return Some(condition);
                }
            }
        })
    }

    /// Returns the conditions of which one has to hold for this one to hold.
    pub(crate) fn disjuncts(&self) -> Vec<&Self> {
        match self.kind() {
            crate::ExecutionConditionKind::Operation(bray_bound_tree::BoundOperator::LogicalOr, operands) => {
                operands.iter().flat_map(Self::disjuncts).collect()
            }
            _ => vec![self],
        }
    }

    fn push_observations<'a>(&'a self, pending: &mut Vec<&'a Self>) {
        match self.kind() {
            crate::ExecutionConditionKind::ValueAlias(left, right)
            | crate::ExecutionConditionKind::Element(left, right) => pending.extend([left.as_ref(), right.as_ref()]),
            crate::ExecutionConditionKind::Slice { .. } | crate::ExecutionConditionKind::Every { .. } => {
                pending.extend(self.children());
            }
            crate::ExecutionConditionKind::Updated { sequence, index, element } => {
                pending.extend([sequence.as_ref(), index.as_ref(), element.as_ref()]);
            }
            crate::ExecutionConditionKind::Operation(_, operands)
            | crate::ExecutionConditionKind::Predicate(_, operands)
            | crate::ExecutionConditionKind::Call(_, _, _, operands, _) => {
                pending.extend(operands.iter());
            }
            crate::ExecutionConditionKind::Tagged(_, subject)
            | crate::ExecutionConditionKind::VariantTest(_, subject)
            | crate::ExecutionConditionKind::Trusted(subject)
            | crate::ExecutionConditionKind::Borrowed(subject)
            | crate::ExecutionConditionKind::Present(subject) => {
                pending.push(subject);
            }
            crate::ExecutionConditionKind::Entry { condition, captured: false } => pending.push(condition),
            crate::ExecutionConditionKind::Observation { owner, contents: value, .. } => {
                pending.extend([owner.as_ref(), value.as_ref()])
            }
            crate::ExecutionConditionKind::Constructed(base, fields) => {
                pending.push(base);
                pending.extend(fields.iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }

    pub(crate) fn observations(&self) -> impl Iterator<Item = &Self> {
        self.observations_except(|_| false)
    }

    pub(crate) fn observations_except(&self, exclude: impl Fn(&Self) -> bool) -> impl Iterator<Item = &Self> {
        let mut pending = vec![self];
        let mut visited = HashSet::new();

        std::iter::from_fn(move || {
            loop {
                let condition = pending.pop()?;

                if !visit_once(&mut visited, NodeIdentity(condition), !pending.is_empty()) || exclude(condition) {
                    continue;
                }

                condition.push_observations(&mut pending);

                return Some(condition);
            }
        })
    }

    pub(crate) fn observes(&self, value: &Self) -> bool {
        self.observations()
            .any(|condition| condition == value || condition.overlaps_observation(value))
    }

    /// Reports whether a completion clause observes its result. Unknown meaning
    /// conservatively retains result authority until the owning query resolves it.
    pub fn observes_completion_result(&self) -> bool {
        self.observations()
            .any(|condition| condition.is_unknown() || condition.is_owned_projection_of(&ExecutionCondition::result()))
    }

    pub(crate) fn observes_live(&self, changed: Option<&Self>) -> bool {
        self.observes_live_where(|value| changed.is_none_or(|changed| value.observes(changed)), |_| false)
    }

    /// Inspect live borrowed observations and uncaptured entry guards, retaining excluded contexts.
    pub(crate) fn observes_live_where(
        &self,
        observes: impl Fn(&Self) -> bool,
        exclude: impl Fn(&Self) -> bool,
    ) -> bool {
        if !self.may_observe_live_value() {
            return false;
        }

        let mut pending = vec![(self, false)];
        let mut visited = HashSet::new();

        while let Some((condition, live)) = pending.pop() {
            if !live && !condition.may_observe_live_value() {
                continue;
            }

            // A shared node reached through a loan must still be inspected as live.
            if !visit_once(&mut visited, (NodeIdentity(condition), live), !pending.is_empty()) {
                continue;
            }

            if exclude(condition) {
                continue;
            }

            if live && condition.observation_path().is_some() {
                if observes(condition) {
                    return true;
                }

                continue;
            }

            match condition.kind() {
                crate::ExecutionConditionKind::Descriptor(..) => {}
                crate::ExecutionConditionKind::ValueAlias(left, right)
                | crate::ExecutionConditionKind::Element(left, right) => {
                    pending.extend([(left.as_ref(), live), (right.as_ref(), live)])
                }
                crate::ExecutionConditionKind::Slice { .. } | crate::ExecutionConditionKind::Every { .. } => {
                    pending.extend(condition.children().map(|part| (part, live)));
                }
                crate::ExecutionConditionKind::Updated { sequence, index, element } => pending.extend([
                    (sequence.as_ref(), live),
                    (index.as_ref(), live),
                    (element.as_ref(), live),
                ]),
                crate::ExecutionConditionKind::Borrowed(value) => pending.push((value, true)),
                crate::ExecutionConditionKind::Entry { condition, captured: false } => pending.push((condition, true)),
                crate::ExecutionConditionKind::Operation(_, operands)
                | crate::ExecutionConditionKind::Predicate(_, operands)
                | crate::ExecutionConditionKind::Call(_, _, _, operands, _) => {
                    pending.extend(operands.iter().map(|value| (value, live)))
                }
                crate::ExecutionConditionKind::Tagged(_, value)
                | crate::ExecutionConditionKind::VariantTest(_, value)
                | crate::ExecutionConditionKind::Trusted(value)
                | crate::ExecutionConditionKind::Projection(_, value)
                | crate::ExecutionConditionKind::Present(value) => pending.push((value, live)),
                crate::ExecutionConditionKind::Observation { owner, contents, kind } => {
                    pending.push((owner, live));
                    pending.push((contents, live || *kind == ObservationKind::Reference));
                }
                crate::ExecutionConditionKind::Constructed(base, fields) => {
                    pending.push((base, live));

                    pending.extend(fields.iter().map(|(_, value)| (value, live)));
                }
                _ => {}
            }
        }

        false
    }
}

/// The root and component path that an observation of `value` names.
fn indexed_path(value: &ExecutionCondition) -> Option<(ExecutionCondition, Vec<bray_bound_tree::StorageProjection>)> {
    match value.kind() {
        // Retaining a borrow preserves that view and its projections. It
        // cannot retain or retire the referent's ownership on its own.
        crate::ExecutionConditionKind::Borrowed(referent) => {
            let (root, path) = referent.observation_path()?;

            Some((root.borrowed(), path))
        }
        _ if matches!(value.owner_identity().kind(), crate::ExecutionConditionKind::Borrowed(_)) => {
            indexed_path(value.owner_identity())
        }
        _ => value.observation_path(),
    }
}
