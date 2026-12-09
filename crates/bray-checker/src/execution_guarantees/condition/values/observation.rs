use super::super::{ExecutionCondition, ExecutionConditionKind as K};
use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use std::sync::Arc;

impl ExecutionCondition {
    pub(crate) fn borrowed(self) -> Self {
        if let Some(payload) = self.nullable_payload_snapshot() {
            return payload.clone().borrowed();
        }

        // A reference to the present wrapper of a nullable's payload is a reference to that nullable.
        if let K::Present(payload) = self.kind()
            && let Some(nullable) = payload.nullable_payload_owner()
        {
            return nullable.borrowed();
        }

        // Owned data that already carries its owner's identity is borrowed as that data.
        if let K::Observation { owner, contents, kind: ObservationKind::Owned } = self.kind()
            && contents.owner_identity() == owner.as_ref()
        {
            return contents.as_ref().clone().borrowed();
        }

        if self == ExecutionCondition::unknown() || self.copied_value().is_reference() {
            // Copying a loan does not create a loan to its private copy context.
            return self.copied_value().clone();
        }

        if self.is_reference_computation() {
            return ExecutionCondition::new(K::Borrowed(Arc::new(self)));
        }

        if let K::Projection(projection, parent) = self.kind() {
            let selected = parent.as_ref().clone().project(*projection);

            if selected != self {
                return selected.borrowed();
            }
        }

        let owner = self.owner_identity();

        if owner.ownership_identity().is_none() {
            return Self::reference_value(ExecutionCondition::unknown(), self);
        }

        if owner == &self {
            ExecutionCondition::new(K::Borrowed(Arc::new(self)))
        } else if owner.is_reference() {
            // Data reached through a loan is borrowed through that same loan.
            Self::reference_value(owner.clone(), self)
        } else {
            Self::reference_value(ExecutionCondition::new(K::Borrowed(Arc::new(owner.clone()))), self)
        }
    }

    /// Refresh reached data while retaining the reference value and its existing access.
    pub(crate) fn with_referent(&self, contents: Self) -> Self {
        if let K::CapturedValue { value, storage } = self.kind() {
            return value.with_referent(contents).captured_value(storage.clone());
        }

        if self == &contents {
            return self.clone();
        }

        let identity = self.owner_identity();

        if *identity == ExecutionCondition::unknown() {
            return ExecutionCondition::unknown();
        }

        // The observed physical context survives a contents update. The enclosing
        // reference retains access to that context without acquiring ownership.
        let previous = match self.kind() {
            K::Borrowed(contents) | K::Observation { contents, kind: ObservationKind::Reference, .. } => {
                contents.as_ref().clone()
            }
            _ => self.clone(),
        };

        if previous.has_same_owner(&contents) && previous.inline_contents() == contents.inline_contents() {
            return self.clone();
        }

        let contents = match previous.value_inside_capture().kind() {
            K::Observation { owner, kind: ObservationKind::Owned, .. } if owner.as_ref() == identity => contents,
            K::Observation {
                owner,
                kind: kind @ (ObservationKind::Owned | ObservationKind::Scalar),
                ..
            } => Self::observation(owner.as_ref().clone(), contents, *kind),
            _ => contents,
        };

        Self::reference_value(identity.clone(), contents)
    }

    /// Replaces current contents without reclassifying the actual descriptor.
    pub(crate) fn with_current_contents(&self, contents: Self) -> Self {
        // A lifted nullable has its payload's identity, not a separate whole-input
        // context. Its retained children already carry the surviving authority.
        if self.observation_kind().is_none() && !self.is_reference() && self.known_presence().is_some() {
            return contents;
        }

        match self.ownership_identity() {
            Some((ObservationKind::Reference, _)) => self.with_referent(contents),
            Some((ObservationKind::Owned, identity)) => Self::owned_value(identity.clone(), contents),
            _ => Self::scalar_observation(self.owner_identity().clone(), contents),
        }
    }

    /// Structural overlays retain the existing value's identity and ownership role.
    pub(crate) fn constructed(base: Self, fields: Arc<[(bray_bound_tree::StorageProjection, Self)]>) -> Self {
        Self::construct_retaining(base, fields, None)
    }

    pub(in crate::execution_guarantees::condition) fn construct_retaining(
        base: Self,
        mut fields: Arc<[(bray_bound_tree::StorageProjection, Self)]>,
        previous: Option<&Self>,
    ) -> Self {
        if fields.is_empty() {
            return base;
        }

        if let K::Present(payload) = base.kind()
            && matches!(fields.as_ref(), [(bray_bound_tree::StorageProjection::NullableValue, value)] if value == payload.as_ref())
        {
            return base;
        }

        if !fields.windows(2).all(|pair| pair[0].0 < pair[1].0) {
            Arc::make_mut(&mut fields).sort_by_key(|(projection, _)| *projection);
        }

        match base.kind() {
            K::DeferredValue { value, frame } => {
                Self::constructed(value.as_ref().clone(), fields).with_deferred_value(Arc::clone(frame))
            }
            K::CapturedValue { value, storage } => {
                let mut updated = storage.as_ref().clone();

                for (field, value) in fields.iter() {
                    updated = updated.with_component(&[*field], value.inline_captured_storage());
                }

                Self::constructed(value.as_ref().clone(), fields).captured_value(updated)
            }
            K::Constructed(base, previous) => {
                // Compose existing immutable snapshots once. Later fields replace
                // earlier contents while preserving untouched components.
                let fields = previous
                    .iter()
                    .chain(fields.iter())
                    .cloned()
                    .collect::<std::collections::BTreeMap<_, _>>();

                Self::constructed(base.as_ref().clone(), fields.into_iter().collect())
            }
            K::Observation { owner, contents, kind } => Self::observation(
                owner.as_ref().clone(),
                Self::constructed(contents.as_ref().clone(), fields),
                *kind,
            ),
            K::Borrowed(contents) => Self::reference_value(
                ExecutionCondition::new(K::Borrowed(Arc::clone(contents))),
                Self::constructed(contents.as_ref().clone(), fields),
            ),
            _ => {
                // A field with its own storage snapshot is explicit until proof
                // drops that metadata. The underlying projection is already
                // represented by the base's data.
                let implicit = |(field, value): &(bray_bound_tree::StorageProjection, Self)| {
                    matches!((field, value.kind()),
                        (bray_bound_tree::StorageProjection::ProductField(field),
                         K::Projection(bray_bound_tree::StorageProjection::ProductField(projected), owner))
                            if field == projected && owner.as_ref() == &base)
                };

                if fields.iter().any(implicit) {
                    fields = fields.iter().filter(|field| !implicit(field)).cloned().collect();
                }

                if fields.is_empty() {
                    base
                } else if let Some(previous) = previous
                    && matches!(previous.kind(), K::Constructed(old_base, old_fields)
                        if old_base.as_ref() == &base && Arc::ptr_eq(old_fields, &fields))
                {
                    previous.clone()
                } else {
                    Self::new(K::Constructed(Arc::new(base), fields))
                }
            }
        }
    }

    pub(crate) fn owned_value(owner: Self, contents: Self) -> Self {
        Self::observation(owner, contents, ObservationKind::Owned)
    }

    pub(crate) fn reference_value(owner: Self, contents: Self) -> Self {
        Self::observation(owner, contents, ObservationKind::Reference)
    }

    /// Data produced without a known scalar payload still has its defining identity.
    pub(crate) fn opaque_scalar(identity: Self) -> Self {
        Self::scalar_observation(identity.clone(), ExecutionCondition::new(K::ScalarValue(Arc::new(identity))))
    }

    pub(crate) fn value_alias(left: Self, right: Self) -> Self {
        let left = left.argument_value(false);
        let right = right.argument_value(false);

        if left.contains_unknown() || right.contains_unknown() {
            return ExecutionCondition::unknown();
        }

        assert!(
            !left.contains_trusted() && !right.contains_trusted() && !left.is_reference() && !right.is_reference(),
            "data aliases require ordinary copied observations: left={left:?}, right={right:?}"
        );

        if left == right {
            return ExecutionCondition::boolean(true);
        }

        let (left, right) = if left < right {
            (left, right)
        } else {
            (right, left)
        };

        ExecutionCondition::new(K::ValueAlias(Arc::new(left), Arc::new(right)))
    }

    pub(crate) fn scalar_observation(owner: Self, contents: Self) -> Self {
        let owner = owner.referent_owner_identity();

        Self::observation(owner, contents, ObservationKind::Scalar)
    }

    pub(crate) fn observation(owner: Self, contents: Self, kind: ObservationKind) -> Self {
        Self::observe_retaining(owner, contents, kind, None)
    }

    pub(in crate::execution_guarantees::condition) fn observe_retaining(
        owner: Self,
        contents: Self,
        kind: ObservationKind,
        previous: Option<&Self>,
    ) -> Self {
        let owner = owner.owner_identity();

        if kind == ObservationKind::Owned && owner == &contents
            || kind == ObservationKind::Reference
                && matches!(owner.kind(), K::Borrowed(referent) if referent.as_ref() == &contents)
        {
            return owner.clone();
        }

        // A physical capture retains the underlying inline observation.
        let observed = if kind == ObservationKind::Reference {
            &contents
        } else {
            contents.value_inside_capture()
        };

        if matches!(observed.kind(), K::Observation { owner: current, kind: current_kind, .. } if current.as_ref() == owner && *current_kind == kind)
        {
            return contents;
        }

        if let Some(previous) = previous
            && matches!(previous.kind(), K::Observation { owner: old_owner, contents: old_contents, kind: old_kind }
                if old_owner.as_ref() == owner && old_contents.as_ref() == &contents && *old_kind == kind)
        {
            return previous.clone();
        }

        ExecutionCondition::new(K::Observation {
            owner: Arc::new(owner.clone()),
            contents: Arc::new(contents),
            kind,
        })
    }

    pub(crate) fn observation_kind(&self) -> Option<ObservationKind> {
        match self.kind() {
            K::CapturedValue { value, .. } | K::DeferredValue { value, .. } => value.observation_kind(),
            K::Observation { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    /// Reached data does not own storage. The reference value retains its access capability.
    pub(crate) fn current_referent(&self) -> Option<&Self> {
        match self.kind() {
            K::CapturedValue { value, .. } | K::DeferredValue { value, .. } => value.current_referent(),
            K::Observation { contents, kind: ObservationKind::Reference, .. } => Some(contents),
            _ => None,
        }
    }

    /// Read one stored loan layer, keeping any descriptor in its referent.
    pub(crate) fn loan_contents(&self) -> Option<&Self> {
        let mut value = self;

        loop {
            match value.kind() {
                K::CapturedValue { value: contents, .. }
                | K::DeferredValue { value: contents, .. }
                | K::Observation { contents, kind: ObservationKind::Scalar, .. } => value = contents,
                K::Borrowed(contents) | K::Observation { contents, kind: ObservationKind::Reference, .. } => {
                    return Some(contents);
                }
                _ => return None,
            }
        }
    }

    pub(crate) fn is_reference(&self) -> bool {
        if let K::CapturedValue { value, .. } | K::DeferredValue { value, .. } = self.kind() {
            return value.is_reference();
        }

        matches!(self.kind(), K::Borrowed(_)) || self.current_referent().is_some()
    }

    /// Built-in computations read values rather than their storage or loan identities.
    pub(crate) fn computed_value(&self) -> &Self {
        let mut value = self;

        loop {
            match value.kind() {
                K::Borrowed(contents)
                | K::Observation { contents, .. }
                | K::CapturedValue { value: contents, .. }
                | K::DeferredValue { value: contents, .. } => value = contents,
                _ => return value,
            }
        }
    }

    /// A scalar storage context and its current copied contents are distinct observations.
    pub(crate) fn storage_contents(&self) -> Option<(&Self, &Self)> {
        match self.value_inside_capture().kind() {
            K::Observation { owner, contents, kind: ObservationKind::Scalar } => Some((owner, contents)),
            _ => None,
        }
    }

    /// A joined value and the source that uses it here. Copies can share a joined name, which
    /// can belong to another variable than the one in the source.
    pub(crate) fn joined_source(&self) -> Option<(&Self, &Self)> {
        let (owner, contents) = self.storage_contents()?;

        contents
            .observations()
            .any(|value| matches!(value.kind(), K::Joined(..)))
            .then(|| {
                (
                    contents,
                    match owner.kind() {
                        K::PostState(_, source) => source,
                        _ => owner,
                    },
                )
            })
    }

    /// The immutable data retained by a scalar copy, independent of its source slot.
    pub(crate) fn retained_scalar_data(&self) -> Option<Self> {
        let (_, contents) = self.storage_contents()?;

        let copied = contents.clone().argument_value(false);

        (!copied.is_unknown()).then_some(copied)
    }

    pub(crate) fn value_inside_capture(&self) -> &Self {
        match self.kind() {
            K::CapturedValue { value, .. } => value,
            _ => self,
        }
    }

    /// Current inline data behind its owning or copy context, retaining captures and loan boundaries.
    pub(in crate::execution_guarantees::condition) fn inline_contents(&self) -> &Self {
        let mut value = self;

        while let K::Observation {
            contents,
            kind: ObservationKind::Owned | ObservationKind::Scalar,
            ..
        } = value.kind()
        {
            value = contents;
        }

        value
    }

    /// The immutable value copied into a new context, retaining its physical capture.
    pub(crate) fn copied_value(&self) -> &Self {
        let mut value = self;

        while let K::Observation { contents, kind: ObservationKind::Scalar, .. } = value.kind() {
            value = contents;
        }

        value
    }

    /// Observe the current reached value. Only checked ownership transitions may move it.
    pub(crate) fn into_referent(self) -> Self {
        match self.kind() {
            K::CapturedValue { value, .. } | K::DeferredValue { value, .. } if value.is_reference() => {
                value.as_ref().clone().into_referent()
            }
            K::Borrowed(value)
            | K::Observation {
                contents: value, kind: ObservationKind::Reference, ..
            } => value.as_ref().clone().into_referent(),
            _ => self,
        }
    }

    /// A typed argument either retains its loan or reads the reached value.
    pub(crate) fn argument_value(self, borrowed: bool) -> Self {
        if borrowed {
            return self.borrowed();
        }

        match self.kind() {
            K::DeferredValue { value, frame } => value
                .as_ref()
                .clone()
                .argument_value(false)
                .with_deferred_value(Arc::clone(frame)),
            K::CapturedValue { value, storage } => {
                let actual = value.as_ref().clone().argument_value(false);

                if value.is_reference() {
                    actual
                } else {
                    actual.captured_value(storage.clone())
                }
            }
            K::Borrowed(contents)
            | K::Observation {
                contents,
                kind: ObservationKind::Reference | ObservationKind::Scalar,
                ..
            } => contents.as_ref().clone().argument_value(false),
            _ => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{ExecutionCondition, ExecutionConditionKind as K};

    use crate::ValueName;
    use bray_bound_tree::StorageProjection;
    use bray_symbols::{SymbolId, SymbolOrdinal, UnionVariantSymbolId};
    use std::sync::Arc;

    #[test]
    fn shape_decorations_keep_data_out_of_stable_loan_identity() {
        let owner = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(0))));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let variant = UnionVariantSymbolId::from_symbol_id(SymbolId::new(900));

        let make = |contents| {
            ExecutionCondition::new(K::Tagged(
                variant,
                Arc::new(ExecutionCondition::constructed(owner.clone(), [(field, contents)].into())),
            ))
            .present()
            .borrowed()
        };

        let before = make(ExecutionCondition::boolean(true));
        let after = make(ExecutionCondition::boolean(false));
        let loan = owner.borrowed();

        assert_eq!(before.owner_identity(), loan.owner_identity());
        assert_eq!(after.owner_identity(), loan.owner_identity());
        assert_ne!(before, after);

        assert_eq!(
            before
                .into_referent()
                .project(StorageProjection::NullableValue)
                .matches_variant(variant),
            ExecutionCondition::boolean(true)
        );
    }
}
