use super::super::{ExecutionCondition, ExecutionConditionKind as K};
use bray_bound_tree::BoundOperator;
use std::sync::Arc;

impl ExecutionCondition {
    /// Preserve existing shared structure after a rewrite that changes no meaning.
    pub(crate) fn reuse_unchanged(&self, rewritten: Self) -> Self {
        if self == &rewritten {
            self.clone()
        } else {
            rewritten
        }
    }

    /// Name new contents by the existing value, independently of an alias slot.
    /// Replaying a mutation retains the defining identity instead of nesting epochs.
    pub(crate) fn post_state(mutation: bray_bound_tree::StorageMutation, identity: Self) -> Self {
        match identity.owner_identity().kind() {
            K::Unknown => ExecutionCondition::unknown(),
            K::Projection(projection, owner) => Self::post_state(mutation, owner.as_ref().clone()).project(*projection),
            K::Input(name) if !name.projections.is_empty() => {
                let root = ExecutionCondition::new(K::Input(crate::ValueName {
                    root: name.root.clone(),
                    projections: Arc::new([]),
                }));

                name.projections
                    .iter()
                    .fold(Self::post_state(mutation, root), |owner, projection| owner.project(*projection))
            }
            K::PostState(_, identity) => ExecutionCondition::new(K::PostState(mutation, Arc::clone(identity))),
            _ => ExecutionCondition::new(K::PostState(mutation, Arc::new(identity.owner_identity().clone()))),
        }
    }

    /// Retain this descriptor observation through later input substitution.
    pub(crate) fn descriptor(&self, kind: super::super::ExecutionDescriptorKind) -> Self {
        let source = match kind {
            super::super::ExecutionDescriptorKind::Reference => self.clone(),
            super::super::ExecutionDescriptorKind::Value => self.clone().into_referent(),
        };

        let identity = source.descriptor_identity();

        if identity.contains_unknown() {
            return ExecutionCondition::unknown();
        }

        let identity = identity.clone().into_referent();

        match identity.kind() {
            K::Descriptor(..) | K::Unknown => identity,
            _ => ExecutionCondition::new(K::Descriptor(kind, Arc::new(identity))),
        }
    }

    /// Observes a checked constant value without introducing storage identity or authority.
    pub fn from_constant(values: &bray_symbols::SemanticValueStore, value: bray_symbols::ConstantValueId) -> Self {
        let borrowed = matches!(
            values.constant_value_data(value).kind(),
            bray_symbols::ConstantValueKind::Borrowed(_)
        );

        let value = values.shared_constant_value_data(values.observed_constant_value(value));

        let observed = match value.kind() {
            bray_symbols::ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
            _ => ExecutionCondition::new(K::Literal(value)),
        };

        if borrowed {
            observed.borrowed()
        } else {
            observed
        }
    }

    /// Retains the predicate's checked subject, or the value containing its marker or address field.
    /// Enclosing aggregates do not replace an independently typed child owner.
    pub fn witness_carrier(&self, containing_value: bool) -> Self {
        let subject = self.clone().into_referent();

        if !containing_value {
            return subject;
        }

        match subject.kind() {
            K::Input(name)
                if name.projections.last().is_some_and(|projection| {
                    matches!(
                        projection,
                        bray_bound_tree::StorageProjection::ProductField(_)
                            | bray_bound_tree::StorageProjection::ActiveUnionPayloadField { .. }
                    )
                }) =>
            {
                let mut owner = name.clone();

                owner.projections = owner.projections[..owner.projections.len() - 1].into();

                ExecutionCondition::new(K::Input(owner))
            }
            K::Projection(
                bray_bound_tree::StorageProjection::ProductField(_)
                | bray_bound_tree::StorageProjection::ActiveUnionPayloadField { .. },
                parent,
            ) => parent.as_ref().clone(),
            _ => subject,
        }
    }

    pub(crate) fn call(
        callable: bray_symbols::CallableInstanceData,
        implementation: Option<bray_symbols::CallImplementation>,
        witnesses: impl IntoIterator<Item = bray_symbols::ImplementationInstanceId>,
        mut arguments: Vec<Self>,
        returned: Option<super::super::ExecutionCallResult>,
    ) -> Self {
        for argument in &mut arguments {
            // Const calls compute from current values, independently of the
            // loan that supplies them. Flow values retain that loan separately.
            *argument = argument.computed_value().without_captured_storage();

            if argument.contains_unknown() {
                return ExecutionCondition::unknown();
            }
        }

        ExecutionCondition::new(K::Call(
            callable,
            implementation,
            bray_base::shared_slice(witnesses),
            arguments.into(),
            returned,
        ))
    }

    pub(crate) fn coerce(
        self,
        values: &bray_symbols::SemanticValueStore,
        source: bray_symbols::TypeId,
        target: bray_symbols::TypeId,
    ) -> Self {
        if matches!(values.type_data(target), bray_symbols::TypeData::Borrow { .. }) {
            return self.borrowed();
        }

        if source != target
            && matches!(values.type_data(target), bray_symbols::TypeData::Nullable(element) if *element == source)
        {
            // The nullable owns a borrow value, not the reached witness carrier.
            // Retain that distinction when the same view is stored or forwarded.
            let value = if matches!(values.type_data(source), bray_symbols::TypeData::Borrow { .. })
                && !matches!(self.kind(), K::Borrowed(_))
            {
                self.borrowed()
            } else {
                self
            };

            value.present()
        } else {
            self
        }
    }

    pub(crate) fn pattern(subject: Self, operator: BoundOperator, expected: Self) -> Self {
        if let K::Variant(variant) = expected.kind() {
            subject.matches_variant(*variant)
        } else {
            Self::operation(operator, vec![subject, expected])
        }
    }

    /// The active tag established by this produced value, through inline data wrappers.
    /// Recognizes an ordinary comparison that establishes nullable absence.
    pub(crate) fn nullable_absence(&self, holds: bool) -> Option<(&Self, &Arc<bray_symbols::ConstantValueData>)> {
        let K::Operation(operator, operands) = self.kind() else {
            return None;
        };

        if !matches!(
            (operator, holds),
            (BoundOperator::Equal, true) | (BoundOperator::NotEqual, false)
        ) {
            return None;
        }

        match operands.as_ref() {
            [left, right] => {
                let (subject, absent) = match (left.kind(), right.kind()) {
                    (_, K::Literal(absent)) => (left, absent),
                    (K::Literal(absent), _) => (right, absent),
                    _ => return None,
                };

                matches!(absent.kind(), bray_symbols::ConstantValueKind::NullableAbsent).then_some((subject, absent))
            }
            _ => None,
        }
    }

    /// Reads nullable payload contents while retaining the extraction's owning observation.
    pub(crate) fn nullable_payload_snapshot(&self) -> Option<&Self> {
        let K::Projection(bray_bound_tree::StorageProjection::NullableValue, owner) = self.kind() else {
            return None;
        };

        let K::Constructed(_, fields) = owner.kind() else {
            return None;
        };

        fields
            .iter()
            .find(|(field, _)| *field == bray_bound_tree::StorageProjection::NullableValue)
            .map(|(_, value)| value)
    }

    /// Reads inline component data with its evaluated physical information.
    pub(crate) fn into_component_data(self) -> Self {
        self.component_data_replacement().unwrap_or(self)
    }

    fn component_data_replacement(&self) -> Option<Self> {
        use bray_symbols::CapturedValueOperation;

        Some(match self.kind() {
            K::CapturedValue { value, storage } => value.component_data_replacement()?.captured_value(storage.clone()),
            K::DeferredValue { value, frame } => {
                value.component_data_replacement()?.with_deferred_value(Arc::clone(frame))
            }
            K::Observation { owner, contents, kind } => {
                Self::observation(owner.as_ref().clone(), contents.component_data_replacement()?, *kind)
            }
            K::StorageValue(CapturedValueOperation::Inline, operands) => Self::storage_value(
                CapturedValueOperation::Inline,
                vec![operands[0].component_data_replacement()?].into(),
            ),
            _ => return self.nullable_payload_snapshot().cloned(),
        })
    }

    /// Returns the elements of a sequence that are all this value.
    pub(crate) fn repeated(self) -> Self {
        Self::new(K::Repeated(Arc::new(self)))
    }

    pub(crate) fn present(self) -> Self {
        match self.kind() {
            K::Unknown => ExecutionCondition::unknown(),
            K::Projection(bray_bound_tree::StorageProjection::NullableValue, value) => {
                if let Some(snapshot) = self.nullable_payload_snapshot()
                    && (matches!(
                        snapshot.kind(),
                        K::Projection(bray_bound_tree::StorageProjection::NullableValue, _)
                    ) || matches!(snapshot.kind(), K::Input(name) if name.projections.last() == Some(&bray_bound_tree::StorageProjection::NullableValue)))
                {
                    return snapshot.clone().present();
                }

                value.as_ref().clone()
            }
            K::Input(name) if name.projections.last() == Some(&bray_bound_tree::StorageProjection::NullableValue) => {
                let mut name = name.clone();

                name.projections = name.projections[..name.projections.len() - 1].into();

                ExecutionCondition::new(K::Input(name))
            }
            _ => ExecutionCondition::new(K::Present(Arc::new(self))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{ExecutionCondition, ExecutionConditionKind as K};

    use crate::ValueName;
    use bray_bound_tree::StorageProjection;
    use bray_symbols::SymbolOrdinal;

    #[test]
    fn raw_descriptor_reads_follow_current_field_data_after_substitution() {
        use crate::execution_guarantees::ExecutionDescriptorKind as Kind;

        let root = ValueName::argument(SymbolOrdinal::new(0));
        let owner = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(1))));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let original = owner.clone().project(field);
        let replacement = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(2))));

        let template = ExecutionCondition::new(K::Input(root.clone()))
            .project(field)
            .descriptor(Kind::Value);

        for current in [original.clone(), replacement.clone()] {
            let contents = ExecutionCondition::constructed(owner.clone(), [(field, current.clone())].into());
            let actual = ExecutionCondition::reference_value(owner.clone().borrowed(), contents);
            let inputs: std::collections::BTreeMap<_, _> = [(root.clone(), actual)].into();

            let observed = template.substitute(
                &|place| place.value_in(&inputs).expect("selected input"),
                &ExecutionCondition::unknown(),
            );

            assert_eq!(observed, current.descriptor(Kind::Value));
            assert_eq!(observed == original.descriptor(Kind::Value), current == original);
        }
    }

    #[test]
    fn descriptor_selection_survives_substitution_without_observing_reached_contents() {
        let input = |ordinal| ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(ordinal))));
        let template = input(0).descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference);
        let owner = input(1);

        for contents in [input(2), ExecutionCondition::unknown()] {
            let view = ExecutionCondition::reference_value(owner.clone().borrowed(), contents);
            let copied = ExecutionCondition::scalar_observation(input(3), view.clone());

            assert_eq!(copied.clone().borrowed(), view);

            for actual in [view, copied.clone(), copied.borrowed()] {
                let observed = template.substitute(&|_| actual.clone(), &ExecutionCondition::unknown());

                assert_eq!(
                    observed,
                    owner.descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference)
                );

                assert_eq!(
                    observed.descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
                    observed
                );

                assert!(!observed.contains_unknown());
                assert!(!observed.observes_live(None));
                assert_eq!(observed.ownership_identity(), None);
            }
        }

        assert_ne!(
            owner.descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
            input(4).descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
            "replacement does not retain the old descriptor"
        );

        assert_eq!(
            ExecutionCondition::unknown().descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
            ExecutionCondition::unknown()
        );

        assert_eq!(
            ExecutionCondition::reference_value(ExecutionCondition::unknown(), input(2))
                .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
            ExecutionCondition::unknown(),
            "known pointee data cannot supply a missing descriptor identity"
        );

        let observed = owner.descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference);
        let contents = [(owner.clone(), input(2))].into();
        let identities = [(owner.clone(), input(4))].into();

        assert_eq!(
            observed.with_equalities(&contents),
            observed,
            "equal data cannot equate descriptor identities"
        );

        assert_eq!(
            observed.with_joined_values(&contents, &Default::default()),
            observed,
            "replacing reached contents cannot replace the observed descriptor"
        );

        assert_eq!(
            observed.with_joined_values(&contents, &identities),
            input(4).descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
            "a real identity transfer must follow the identity map rather than new contents"
        );
    }
}
